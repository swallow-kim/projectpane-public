# 변경 내역

## 2.4.0 — Unreleased

### New

- **SSH 서버** (SSH servers) is a new group at the end of **내 PC** (This PC). Folders on a server open as tabs like any other, with the same sorting, name filter, shortcuts, favorites and presets. Add a server with **서버 추가…** (Add a server…), or open a host from `~/.ssh/config`, which is listed without being added. The OpenSSH client of Windows logs in, so your keys, config and `known_hosts` work as in a terminal. It has to be version 8.6 or newer, and is only needed for servers. All tabs and projects share one connection to a server, and a connection that nothing uses ends after 30 minutes.
- **A password is stored only if you want it.** Tick **이 PC에 비밀번호 저장** (Save the password on this PC) in the login window, and it is kept in Windows Credential Manager. Other programs of the same Windows account can read it there. **서버 정보… → 저장한 비밀번호 지우기** (Server details… → Remove the stored password) removes it. No login window comes up by itself, and when the key of a server has changed, the login stops before a password is sent.
- **Copy to, from and between servers** with copy and paste or by dragging. The app looks at everything first and asks once if names are taken. **덮어쓰기** (Overwrite) is offered only for a copy to a server, where it also merges folders with the same name. A download skips what is there or takes new names, so nothing on this PC is replaced. Items are moved only within one server; between this PC and a server, or between two servers, copy them.
- **Manage files on a server:** new folder, new file, rename, move and **권한 바꾸기…** (Change permissions…). A server has no Recycle Bin, so Delete asks first and then deletes for good.
- **Edit files on a server.** A double click opens a copy in VS Code, or in Notepad without VS Code, and every save uploads it. When the file on the server has changed meanwhile, nothing is uploaded until you have chosen what to do. The copy stays on this PC until you choose **편집 끝내기** (End editing) or start the app the next time. What is not on the server by then is kept and shown.
- **Archives on the server.** **서버에서 압축하기…** makes a tar.gz or zip file and **서버에서 압축 풀기** extracts one into a new folder. The server's own `tar`, `zip` and `unzip` do the work, and nothing is downloaded.
- **From a server to File Explorer.** Drag items of a server into File Explorer or onto the desktop, or copy them and paste them there. Be careful when File Explorer asks whether to replace a large file: it empties the old one first, so the file on this PC can be gone if the connection is lost for good halfway. Download such files to a pane of the app instead.
- **A folder on a server can be the root of a project.** Type `sftp://server/path` as the root or choose it with **서버 폴더…** (Server folder…). The folder tree, **파일 찾기** (Find files) and the comparison of two panes work on servers as well, and **여기서 SSH 터미널 열기** (Open an SSH terminal here) opens a terminal in the folder that is shown.

### Changed

- A pane that was taken to **내 PC** (This PC) is still there after it was hidden and shown again. Before, it began at the root of the project.
- The tab that takes the place of the last one you close opens at the root of the project, as a new tab does. Before, it was at This PC.
- **파일 찾기** (Find files) ends the running search as soon as its text changes, not only when the next search begins.
- A new installation starts in Korean if that is the display language of Windows, and in English otherwise. Before, it always started in Korean. Where the app has been used before, an update does not change the language.
- The installer is in English when the language of Windows is neither Korean nor English. Before, it was in Korean then.

### Fixed

- A folder that has more items than the list can show is no longer compared with the other pane. With a name filter the app did not notice that the list was incomplete, and files could be shown as missing.
- Closing the search window, or pressing its shortcut, right after switching between its tabs **이동** (Go to) and **파일 찾기** (Find files) no longer moves the focus back to the tabs.

### Upgrade notes

- Project files are unchanged, and versions back to 2.0.x read them. Paths on servers are kept beside them in the app's own settings. In an older version a project with its root on a server opens at the drive named in its file, usually `C:\`, and a server tab shows This PC (an empty tab before 2.2.0). Back in 2.4.0 both return, unless the older version changed them.
- Uninstalling the app does not remove stored passwords. Remove them in the app first, or delete the entries that begin with `ProjectPane/` in Windows Credential Manager.

## 2.3.2 — 2026-12-30

### Changed

- **Pasting cut items moves them at once.** The dialog that asked to check the destination and then to run the move is gone. Nothing is overwritten, as before: when the destination already has an item with the same name, nothing is moved, the status bar says so and the cut is kept for another folder.
- **Shift+dragging between panes asks once instead of twice.** The dialog opens with the items and the destination already checked, so one click on **실행** (Run) or Enter moves them and Esc leaves everything where it is. Dragging without Shift still copies without asking.
- **이동...** (Move to...) in the right-click menu still opens its dialog, because the destination is typed there. The dialogs that offer a copy when a move is not possible, and those for deleting, are unchanged.

### Fixed

- **Items cut in one project can be pasted in another.** Switching projects dropped the cut, so pasting said that the cut items were gone. A cut now stays until it is pasted, cancelled with Esc or replaced by another copy or cut, until something else is put on the Windows clipboard, or until the app is closed. Copied items that Windows did not accept stay as well.
- Switching the project while many items are still being collected for Ctrl+C or Ctrl+X no longer drops them without a message. The app finishes collecting them if it can, and otherwise says that they have to be selected again. Before, the next paste could then copy older items from the Windows clipboard.
- **Moving many items with long paths no longer stops partway.** The app stopped the move when its record of the results was full, so with about 1,000 files in folders with long names the last hundred or so stayed behind. All of them are moved now. When the paths are that long, the results list the destination only for the first item, as all items go to the same folder. If even the list of items is too long for the record, or a folder with that many long paths goes to another drive, nothing is moved and the app offers to copy instead, as before.
- **Keys pressed while the list is not ready are no longer ignored.** Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+A, Delete and Alt+Enter did nothing and said nothing while a folder was being read or refreshed, while a sort or filter was being applied, and mostly also while Ctrl+A was still selecting. The arrow keys and the letters typed to jump to a name were ignored during a refresh, a sort or a filter. The app now keeps these keys in the order they were pressed and runs them as soon as the list is ready, so Ctrl+A followed at once by Ctrl+X cuts everything. The pane's bottom row shows what is waiting, and Esc forgets it. If the list has not been read within 3 seconds, or if the selection, the sort or the filter has changed or the folder was left meanwhile, they are not run and the app says so. A waiting Ctrl+V does not depend on the selection, the sort or the filter, but it pastes only what was last copied or cut in the app when it was pressed: if that copy or cut fails, or something else is copied or cut in the app meanwhile, nothing is pasted. With two panes, the copy or cut pressed last stays the last one, also when an earlier one had to wait for its list.
- Ctrl+A pressed right after a refresh no longer falls back to the earlier selection.
- Shift+dragging other items to another pane no longer makes an earlier cut impossible to paste.

## 2.3.1 — 2026-12-30

### New

- **Rename in the list.** F2, the right-click menu and the rename button now edit the name right over its row, as File Explorer does, with the part before the extension selected. Enter or a click elsewhere applies the name and Esc cancels. A name that is taken or not allowed keeps the field open and says why, and a changed extension is still confirmed first. **더 보기 → 설정 → 이름 변경** (More → Settings → Rename) brings the dialog back.

### Changed

- **Pasting into the folder the items came from makes a copy at once**, named like File Explorer's: `report - Copy.txt`, then `report - Copy (2).txt` (`보고서 - 복사본.txt` in Korean). It no longer opens a dialog, also when the files were copied in File Explorer. Dragging within the same folder still asks.
- When a copy meets another item with the same name, the dialog offers a free name for a single item, ready to change or to accept with Enter, instead of an empty field. For several items it can copy those whose names are taken under a new name. Nothing is overwritten, as before.
- The copies made this way and a renamed item are selected when they are done, unless you selected something else meanwhile.
- The right-click menu keeps its length once it is open. Before, the items of installed programs joined it a moment later and pushed the others away. The programs and their registered commands are now read right after the app starts, so they are in the menu from the beginning, and the menu still opens without a wait. Only a menu opened in the first moment after the start, before that read has ended (about half a second here), still gets them late. It also keeps its items while the list refreshes behind it.
- **프로그램 더 보기** (More programs) is a new submenu for what can only be asked for at the moment of the right-click: the items of programs that build their own menu, such as ALZip and Beyond Compare, and the commands registered for one file type. It is there only when one of them is turned on in **우클릭 메뉴에 표시할 프로그램** (Programs in the right-click menu), always at the same place, with a line between two programs, and says when it is still loading or has nothing for the selection.
- The text of the menus is 12px in 24px rows, the size of Windows' own menus, instead of 13px in 28px rows, so it is no longer larger than the text around it and a long menu is shorter.

### Fixed

- **연결 프로그램…** (Open with) opens the Windows dialog again. For a file that already has a program it failed with "no app is associated with this file"; it only worked for files without one.
- The folder search of Everything is on by default in every language of Everything. Only its English name was recognised, so with the Korean Everything it had to be turned on in the settings.
- Near the right edge of the window, a submenu of a submenu opens to the left as well instead of covering the menu it came from.

## 2.3.0 — 2026-12-29

**After this update some items may be missing from your right-click menu.** Commands that other programs registered in Windows, such as Open Git Bash here, Open Git GUI here and Send with Tailscale, are now shown only when you turn them on, and Windows PowerShell is shown by itself only where PowerShell 7 is not installed. To bring one back, open **더 보기 → 설정** (More → Settings) and tick it under **우클릭 메뉴에 표시할 프로그램** (Programs in the right-click menu).

### New

- **VS Code로 열기** (Open in VS Code) and **Visual Studio로 열기** (Open in Visual Studio) in the right-click menu, for the folder from its empty space and for the selected files and folders, up to 128 at once. ProjectPane looks for the installed programs itself, so the items are there even if the program did not add itself to the Windows right-click menu. Visual Studio opens a folder or a solution as such and other files in its editor; it opens one folder at a time, and says so when more are selected.
- **우클릭 메뉴에 표시할 프로그램** (Programs in the right-click menu) in the settings lists the programs installed on this computer, with one box for the empty space of a pane and one for files and folders. PowerShell 7, VS Code, Visual Studio and the folder search of Everything are on by default. Commands registered for one file type only share one row.
- Programs that build their own right-click menu, such as ALZip and Beyond Compare, can be turned on in the same list. Their items, submenus included, then appear in ProjectPane's own menu for one or several selected files and folders and for the empty space, and a submenu opens with a click or →. They are all off by default, because turning one on runs that program's code at every right-click. It runs in the helper process that also builds the Windows menu: one that does not answer within three seconds, or makes that process end, is left out until the app is restarted, and the others stay. Items a program draws only as a picture, programs registered for one file type and programs that use only the new Windows 11 menu are not listed; use **Windows 메뉴 보기** (Show Windows menu) for those.
- Commands registered for all folders in Windows' `Folder` class, such as Everything's folder search, can be shown in the right-click menu of a folder.

### Changed

- The menu of the empty space is easier to reach: right-clicking the bottom row of a pane opens it too, and a list always ends with two empty rows, so there is room below the last file in a long folder.
- A right-click menu lists up to 64 registered commands instead of 16. Visual Studio's own "Open in Visual Studio" command, and VS Code's where ProjectPane found VS Code, are replaced by the new items.
- The installed programs are read when the first menu opens after the app starts and again whenever the settings open, so a newly installed program no longer needs a restart.

### Fixed

- Esc and the arrow keys keep working in a right-click menu whose file was deleted while the menu was open.

### Upgrade notes

- Project files are unchanged. The chosen programs are kept in the app's own settings, which older versions ignore.

## 2.2.0 — 2026-12-21

### New

- **내 PC** (This PC), the place above every drive. **Up one level** (Alt+↑) from the root of a drive or share shows it, and a tab without a folder shows it too. It lists the drives, the network drives Windows reconnects at sign-in (also while they are not connected), the network locations added in File Explorer with "Add a network location", and the installed WSL distributions. Arrow keys and Enter, or a double click, open a place; F5 reads the list again. Nothing here can be copied, moved or deleted.
- The list appears at once: it is read from what Windows has registered, without opening a drive, contacting a server or starting WSL. The volume name and free space of each drive arrive separately, and a drive that does not answer within three seconds is listed without them.
- A project can take **내 PC** as its root: tick **내 PC를 루트로 사용** (Use This PC as the root) when creating or editing a project. New tabs of such a project start at This PC, addresses are drawn from the project's name followed by the drive, and the folder tree and **Find files** work on the drive of the active pane.
- **찾아보기…** (Browse) beside the root path of a new or edited project and beside the folder path of a favorite opens the Windows folder dialog and fills the path. Nothing is saved until the dialog's own button is pressed. The Windows dialog runs in the helper process.

### Changed

- **설치 후 다시 시작** (Install and restart) in the update dialog no longer needs a saved project. Without one the dialog says that the open tabs will not be restored after the installation. In a project that is read-only (recovery mode) the button stays off, and the dialog now says why.
- An empty tab is called **내 PC** instead of **실제 폴더** (Folder) and shows the list of places instead of an empty pane.

### Fixed

- The file list keeps the keyboard after moving to another folder. Before, opening a folder with Enter or going up or back with Backspace, Alt+↑ or Alt+← could leave no pane with the keyboard, so the next arrow key did nothing until the list was clicked again.

### Upgrade notes

- Project files are unchanged, so 2.0.x and 2.1.x read everything 2.2.0 saves. Whether a project is rooted at This PC is kept in the app's own view settings; an older version shows such a project rooted at the drive its file names (the first fixed drive, usually `C:\`), and shows a This PC tab as an empty tab.

## 2.1.1 — 2026-12-16

### Changed

- Going back to 2.0.x works again after the folder tree or New file was used. Whether the tree is shown and how wide it is are still kept for each project, but in the app's own view settings, like the column widths, and no longer in the project files. Restoring a preset therefore leaves the tree as it is. A tree you had shown in 2.1.0 is taken over.
- A file made with New file is listed under **Jobs** only until the app closes; it is no longer written to the operation log.
- The setting "앱 메뉴를 열 때 Windows 메뉴를 미리 준비(우클릭마다 Windows 확장이 실행됩니다)" (prepare the Windows menu when the app menu opens) is now on by default, so **Show Windows menu** opens sooner. The menu is prepared in the helper process and the app menu does not wait for it. If you have changed this setting before, your choice stays.

### Fixed

- Panes no longer stay at "Reading…" for good after switching projects while the folder being left has not answered yet, for example while WSL is still starting or a network drive is slow. Every later project was affected too, until the app was restarted. This was in every version since 2.0.0.
- Switching to a project whose folder is large enough to still be read at that moment no longer ends in a "busy" error in that pane.
- Clicking project tabs quickly one after another no longer fails with "The project action failed" while the project clicked before is still being loaded: the project clicked last opens as soon as that loading is over, and the ones clicked in between are not loaded.
- Clicking the tab of the project on screen while another project is still loading stays on it, with its tabs and history as they were; before, the click did nothing and the other project opened.
- When project tabs are clicked quickly, a reading that was called off before its process had started is no longer carried out, so the next project's folder in that pane does not wait for it.
- Folders in the folder tree that did not answer in time are read again, at most once a minute, when a pane lists a folder on the same drive. Before, the message stayed until F5 or until the folder was closed and opened.
- One record in the operation log that the app cannot read, such as one from a newer version, no longer stops all file operations. It is passed over and left as it is, and the diagnostic log says so without naming it.
- A command chosen while the Windows menu is still being prepared, such as Delete or Open right after a right-click, waits for that short step instead of being refused as busy.

### Upgrade notes

- 2.1.1 clears the New file records of 2.1.0 from the operation log when it starts. It takes the folder tree out of a project's files the first time that project is opened. A project whose tree was shown in 2.1.0 and that has not been opened in 2.1.1 yet still cannot be read by 2.0.2 and older.

## 2.1.0 — 2026-12-16

### New

- Right-clicking the empty space of a pane now offers **탐색기에서 해당 폴더 열기** (Open this folder in Explorer), **Windows PowerShell 열기** (Open Windows PowerShell, version 5.1 started in the current folder), **PowerShell 7 열기** (Open PowerShell 7, shown only where PowerShell 7 is installed; found when the menu first opens after the app starts) and **Windows 메뉴 보기** (Show Windows menu, the Windows right-click menu of the folder itself).
- **새 파일** (New file) in the right-click menu and next to **새 폴더** (New folder) below each pane creates an empty file. The suggested name is a text document; any extension, or none, can be typed instead. An existing file of that name is never replaced.
- When the project tabs do not fit in the top row, a thin scroll bar lies over their bottom edge. Drag it, or turn the mouse wheel over the tabs, to scroll them sideways. It takes no room from the tabs and is not drawn while they all fit.
- A folder tree beside the panes (Ctrl+Shift+E, or "Show folder tree" in the More menu and the quick palette). It starts at the project folder and follows the active pane: the folder shown there is highlighted and the folders above it open by themselves. Click a folder, or press Enter on it, to open it in the active pane; the arrow in front of it, or Left and Right, opens and closes it in the tree only. A folder outside the project is shown below its drive or share while the pane is in it. Drag the edge of the tree to set its width (160 to 600 pixels). The tree is off until you show it, and whether it is shown and how wide it is are saved with each project.
- The tree reads only the names of the folders inside a folder you open, when you open it, on F5 and when the followed pane lists that folder again. It keeps no index, adds no folder watching and does not look ahead, so a folder keeps its arrow until it is opened once and found to hold no folders. Its reads run in a process of their own that ends after 10 seconds without use and when the tree is hidden; a folder that does not answer within 8 seconds says so on its row. At most 10,000 folders are shown inside one folder.

### Changed

- Commands registered in Windows, such as Open in Visual Studio or Open Git Bash here, are listed directly in the right-click menu in a group of their own between separators, for files, folders and empty space. The "More commands" submenu is gone.
- "Windows menu" in the right-click menu is now called "Show Windows menu" (Windows 메뉴 보기).
- The down-arrow button of the top row is now **Check for updates** (업데이트 확인): it opens the update dialog and checks at once, and carries a dot when a new version is available. The job lists it used to open are in the More menu as **Jobs** (작업 기록); the More button and that item carry a dot while a job is running or needs review.

### Fixed

- The tab of a project created while the project tabs do not all fit is scrolled into view; before, it was added out of sight.

### Upgrade notes

- Once the folder tree has been shown in a project, 2.0.2 and older cannot read that project's saved working state (or its preset, if saved since). Projects where the tree was never shown are saved exactly as before.
- Once a file has been created with New file, 2.0.2 and older cannot read the operation log: they show no file operations and report that the service needs a check. Projects are not affected.

## 2.0.2 — 2026-12-12

### New

- A diagnostic log you can hand over when reporting a problem. **More → Settings → Reporting a problem** shows the log folder and opens it in File Explorer. Besides start and stop, the log now records the app, Windows and WebView2 versions at start, the name and error code of each command that failed (normal endings such as a cancelled listing are left out, and one failure that keeps repeating is written three times at most), and errors the window did not handle, with paths and quoted text in their message masked. Each line carries a readable UTC time next to the millisecond timestamp. File names and paths are still never recorded, and nothing is sent anywhere. The three log files grow to 512 KB each (64 KB before), 1.5 MB in all.
- Getting started guides in Korean and English ([한국어](docs/getting-started.ko.md), [English](docs/getting-started.md)): installing, the first project, everyday use, updates, known limitations and what to send with a problem report.

### Fixed

- A tab closed right after typing in its name filter came back from Ctrl+Shift+T without the filter. Text still inside the filter's typing delay is now applied before the tab closes.

## 2.0.1 — 2026-12-11

### Changed

- Choose the project color while creating a project. The new project dialog ([+] at the end of the project tabs) shows the same nine choices as Edit project: eight colors and the Windows accent color, which stays the default. The chosen color is saved with the project in the same write as the project itself, so its tab and the active pane use it from the start. Edit project still changes it later, and Duplicate keeps the original's color.
- The top row is now the window's title bar: Windows no longer draws its own title bar above it, so the panes gain one row. Minimize, Maximize/Restore and Close buttons (46px, as in Windows; Close turns red on hover) sit at the right end of the row and can be reached with Tab. Drag an empty part of the row to move the window (Aero Snap and Win+arrow keys keep working), double-click it to maximize or restore, and right-click it or press Alt+Space for the Windows window menu. The window keeps its native resize borders, shadow and, on Windows 11, rounded corners. The row dims slightly while the window is inactive. While a dialog such as Settings is open, the bar still moves, maximizes, minimizes and closes the window. Project tabs are selected and reordered as before. The window title is still set for the taskbar and Alt+Tab. Windows 11 snap layouts on hovering the maximize button are not offered.
- The "Layout" menu of the top row is renamed "Preset" (Korean: "배치" → "프리셋"); its items are still Save preset, Restore preset and Delete preset.
- The file list no longer draws a frame around itself when it has keyboard focus; the active pane's border and the focused item's ring show focus.

## 2.0.0 — 2026-12-11

A new look, three-pane layouts, file name search inside a project and a side-by-side folder comparison. Projects are saved in a new format (version 2) that 1.x cannot read; see the upgrade notes before you install.

### New

- Find files in a project (Ctrl+Shift+F, or the "Find files" side of the quick palette). Type part of a file or folder name (at least 2 characters, or 1 with `*` or `?`); matches appear as the search runs. Without wildcards the name must contain the text; with `*` and `?` the whole name must fit the pattern. Case is ignored. Enter opens the containing folder in the active pane with the match selected; Ctrl+Enter opens a matched folder itself. There is no index: each search walks the project folder on request and stops at 50,000 checked items or 2,000 results (the status says the results are partial), when you change the text or when you close the palette. It never enters `.git`, `node_modules`, `target`, `dist`, `.venv` or `__pycache__`, and never follows junctions or symbolic links.
- Compare two panes (Ctrl+Shift+D, or "Compare two panes" in the More menu). The folders shown in the active pane and the pane used before it are compared by name, ignoring case, and each entry that differs gets a badge: "only here", "newer" (modified more than 2 seconds later), "size differs" (same time, different size) or "kind differs" (a folder on one side, a file on the other). Folders that exist on both sides are not compared inside. A strip above each compared pane counts the differences and offers "Select differing", ready to copy to the other pane, and "Turn off compare". A folder with more than 20,000 items is not compared. The comparison follows changes to either folder and ends when you switch projects or hide one of the two panes.
- Three-pane layouts: one tall pane on the left or on the right of two stacked panes. Both splitter positions and the side of the tall pane are saved with the project.
- Themes: System (follows Windows light or dark mode, the default), Light and Dark, in Settings. The title bar follows the theme. Windows high-contrast themes use the system colors.
- Project colors. Edit a project to give it one of eight colors (teal, blue, violet, pink, red, amber, green, slate) or keep the Windows accent color. The open project's color marks its tab, the active pane and selected items.
- Delete a project's preset ("Layout" menu → "Delete preset"). The working state and files are not changed.

### Changed

- One top row: project tabs (with a [+] button for a new project) on the left; layout pictures, the "Layout" menu (save, restore or delete the preset), the search button (Ctrl+Shift+P), the Jobs button and the More menu (compare, Settings, favorites, updates, Help) on the right. The project management menu, the header language selector, the separate copy and file-operation buttons and the update button are gone: Edit, Duplicate and Remove from list are on a project tab's right-click menu (or the Menu key / Shift+F10), the language is in Settings, both job lists are under Jobs, and updates are in the More menu, which shows a dot when an update is available.
- Panes: the address shows the project name followed by the folders below the root (click a folder to go there, click elsewhere or press Ctrl+L to edit the full path); each pane has a letter (A–D) at the end of its tab row; new folder, rename, copy, cut, paste and delete are in a row at the bottom of each pane next to the item and selection count. Sorting is by column title only (the sort selector is gone); right-click the column titles to switch "Folders first". File extensions are drawn fainter. Panes sit 2 px apart.
- The pane menu has "Copy to..." and "Move to..." for copying or moving the selection to a folder you choose.
- A status bar at the bottom of the window shows notices, the transfer status, the running copy or delete job, the save state, and the version with its release date. Notices no longer push the panes down: each takes one line, and the notices button opens them in full.
- The window title shows the open project's name ("Website redesign - ProjectPane") instead of the version.
- Opening a folder focuses its first item without selecting it, as File Explorer does.
- Switching projects no longer flickers. The project you leave stays on screen until each visible pane of the next one can show its saved scroll position (at most 0.35 seconds), then tabs, layout and lists change at once. No empty lists, "Loading..." rows or top rows are shown on the way, and each tab returns to the item that had focus, without selecting it. Measured on this release at 60 frames per second; 1.11.0 showed up to 5 empty frames and 2 to 4 frames of a selected first row per switch.
- Projects no longer get a preset copied from the screen when they are made. A new project opens with two panes at its root; a preset exists only after "Save preset". "Restore preset" and "Delete preset" are unavailable, with the reason shown, while no preset is saved. Duplicating a project keeps its preset and color and opens with the original's working state.
- Icons are Fluent System Icons (MIT) instead of Lucide.
- The developer-only synthetic 100,000-row tab is no longer part of the app.

### Fixed

- Installing an update after using the Windows menu no longer fails because the menu's helper process was still running; it is now closed with the other helpers before the installer starts.
- Closing the app while an update is waiting no longer ends the Windows menu's helper and then keeps the app open anyway.
- A pane no longer shows "Changes detected" for the app's own paste, delete, rename, new folder, move or archive in that folder. Changes from other programs are still shown.
- Switching to a project that has no saved working state yet (a new project, or one made by 1.x) no longer shows the "could not restore or apply saved state" notice. A damaged working-state file still does.

### Upgrade notes

- **Storage format 2.** Project files (`<id>.project.json`) and working-state files (`<id>.session.json`) under `projects-v1` in the data folder are written in format 2 from now on. 2.0.0 reads format 1 files and rewrites each one in format 2 the next time it is saved; a file that is not saved again stays in format 1. The project list (`manifest.json`), favorites and settings files keep their format.
- **No downgrade.** 1.11.0 and earlier cannot read format 2 files and will not open projects saved by 2.0.0: started on such data, 1.11.0 leaves those projects out of its list or opens them read-only in recovery mode, without changing any file. Going back to 1.x is not supported.
- **Backups.** The first time 2.0.0 saves a format 1 project or working-state file, it first keeps the original as `<id>.project.v1.json` or `<id>.session.v1.json` next to it. That copy is made once and never replaced. If it cannot be written, the save is stopped and the original is left as it was. As before, each save also keeps the file it replaces as `<name>.json.bak`. The v1 copies only help if you go back by hand; to return to 1.x cleanly, close 1.11.0 and copy the whole `%LOCALAPPDATA%\com.swallowkim.projectpane\foundation` folder before installing 2.0.0.
- **Presets from 1.x.** A 1.x project that was never saved, renamed or edited (revision 0) only had the preset that 1.x copied from the screen when it was made. 2.0.0 treats it as having no saved preset, so "Restore preset" stays unavailable until you save one. Its working state is not affected. Every other 1.x project keeps its preset.

## 1.11.0 — 2026-12-10

- The Windows menu (Shift+right-click, Ctrl+Shift+F10 and "Windows menu") is now built and shown by a separate helper process (`projectpane-read-worker.exe --shell-menu`) instead of a thread inside the app. If a Windows shell extension crashes or hangs while the menu is being built, the app keeps running and shows a message; the next time the menu is opened a fresh helper starts. Extension DLLs and their memory are loaded in the helper, not in the app (the helper held about 33 MB of private memory after its first menu build in a measurement outside the installed app).
- The helper starts the first time it is needed (warm-up or the first Windows menu) and stays until the app closes. After 3 abnormal helper exits in one run, warm-up and prebuild are skipped, but a Windows menu you open is still tried with a new helper.
- If the helper has not started building the menu 10 seconds after the request (for example because an extension is stuck in warm-up), or building takes longer than 10 seconds, the helper is ended and a message is shown. The 10 seconds start again when the helper begins building. There is no time limit while you are choosing an item.
- When Windows does not let the menu's window come to the front (for example you clicked another app just before the menu was ready), the menu is not shown and this is no longer reported as busy. The check that the app is the foreground window is unchanged.
- Programs opened from the Windows menu (for example with "Open with") keep running after the app closes, as before this release.
- If you close the app while a Windows menu request has not returned, the helper is ended after 5 seconds so the app can close. A window an extension opened inside the helper, such as Properties, closes with it, as it did when the app closed before.
- A new phase, "invoking", is reported while the chosen command is handed to the extension; it adds no new text on screen.
- New messages: the helper exited, an extension is unresponsive, extensions failed repeatedly in this run (use the app menu), and a command was interrupted (the app still asks you to check whether the command ran).
- Shift+right-click, the "preparing" indicator, warm-up and the optional prebuild setting behave as before. No settings changed and no new dependencies were added. The helper is per-monitor DPI aware, set when it starts.

## 1.10.0 — 2026-12-10

- New setting "Apply folder changes item by item (experimental, local drives only)", off by default. When it is on and a pane shows a local folder that keeps changing, the pane applies only the created, renamed, removed and resized items to the list instead of reading the whole folder again. Selection, focus and scroll position are kept, and a change shows in about 1 second while the pane is syncing. Turning the setting on does not re-read open folders: a list that is already open applies changes item by item after its next full read, so the first change after turning it on is read in full once.
- With the setting on, a pane whose folder could not be read is read again when the window regains focus or a file operation ends, as with the setting off. A failed change tracker lets go of its folder handle at the next request instead of at the next sync.
- A pane that falls back to a full read keeps the usual 3-second interval until a sync applies again. The pane reads the whole folder again, as in 1.9.0, when the change buffer overflows, the folder is on a network drive or is not tracked, tracking fails, more than 4,096 names or 1 MiB of names are waiting, more than 1,500 changes arrive at once, the list is at its entry limit, the watched folder itself is replaced or renamed, or a short (8.3) name cannot be matched.
- A change that moves an item past the filter or the sort order (a rename out of the filter, a size change under size sorting) hides, shows or moves the row correctly.
- Local drives only; with the setting off, or on a build other than Windows, behavior is unchanged from 1.9.0.

## 1.9.0 — 2026-12-10

- Copy, Cut and Paste are now one set. Ctrl+C copies the selection to the app and to the Windows clipboard, so it also pastes in File Explorer. Ctrl+X cuts inside the app only: Windows gets a marker but no file list, so File Explorer cannot paste a cut, and the status line says so. The pane menu has Copy, Cut and Paste (plus the two path copies) in place of the five earlier clipboard items, and the toolbar has three buttons; Paste is always available.
- Ctrl+V decides what to paste. If the Windows clipboard still carries the app's own marker, it uses the app's own record: a copy starts a copy job and a cut opens the move confirmation. Otherwise it copies the files on the Windows clipboard. A cut whose clipboard was replaced by another program is cancelled with a message; pressing Ctrl+V again pastes from Windows.
- Items cut in another program, such as File Explorer, are never moved. A confirmation dialog offers a copy instead, and the originals stay where they are.
- Fix: files copied in File Explorer now paste with Ctrl+V. Explorer marks its copies as "copy or link", and earlier versions accepted only a plain "copy" mark and refused them.
- If the Windows clipboard cannot be read, nothing is pasted. Copy and cut read only the clipboard's change number, so they no longer depend on what another program left on the clipboard; a copy or cut is cancelled only if that number cannot be read or changes while the items are collected. If only writing to the Windows clipboard fails, the copy stays usable inside the app and a warning is shown; the warning mentions another program only when the clipboard was busy or denied, and otherwise suggests selecting fewer items or items from one folder.
- A cut that was switched to a copy (for example over 1,024 items, or storage where a safe move is not supported) asks again every time it is pasted, even after its first copy dialog was cancelled. A move that the move dialog switched to a copy no longer reports the cut items as already moved.
- Esc after a copy clears only the app's record; when the copy is also on the Windows clipboard, the message says it stays there. Esc after a cut says the cut was cancelled.
- Ctrl+Shift+C now copies the absolute path of the selection as text. Ctrl+Shift+V works like Ctrl+V in 1.9.0, shows a one-time notice, and will be removed in the next version.
- Internal: `publish_copy_capture`, `mark_cut_clipboard` and `clipboard_state` are added. `clipboard_sequence` stays and is used by copy and cut; it reads only the clipboard's change number.

## 1.8.0 — 2026-12-09

- The file list shows Windows file-type icons: one per extension, and one for folders. The Type column shows the Windows type name (for example "Text Document") when the app language matches the Windows display language; otherwise it keeps the previous labels. Programs, shortcuts and icon files (`.exe`, `.lnk`, `.ico`) show the generic icon for their type, not their own icon, and links keep their previous icon. Until an icon has loaded, the previous icon is shown.
- Click a column title to sort by it; click it again to reverse the order. The sorted column shows ▲ or ▼. The Type column sorts by extension even when it shows Windows type names. The sort selector and direction button in the toolbar stay in sync.
- New setting "목록에서 글자를 치면" (when typing in the list) with two choices. "필터 시작" is the previous behaviour and stays the default. "해당 항목으로 이동" moves the selection by name: a single letter moves to the next name that starts with it, after the focused item (typing it again keeps cycling through those names), and letters typed within 1 second move to the first name that starts with them. Jumping is not available during IME composition. Closing the Settings dialog returns focus to the Settings button.
- The window no longer asks on a timer whether a watched folder changed, how a file operation progresses or whether the copy and delete job list changed; the app's core tells it when one of them changes. While a file operation runs, its progress is sent at most four times a second, and when nothing changes the window is not woken. The window still checks every 30 seconds as a safety net.
- The scroll position of a list is saved once scrolling stops (after 150 ms) instead of on every scroll event, and immediately when you leave the folder, tab or project.
- Double-click or Enter on a junction or symbolic link to a folder opens the folder at the link's own path, and on a link to a file opens the file. Everything else about links is unchanged: a selected link cannot be copied, moved, deleted, sent to the Recycle Bin, compressed or shown in the Windows menu, and file operations on items inside a junction are still refused. A link whose target is missing reports that the item was not found (the message now says that a link's target may be missing); a link Windows cannot follow, such as a loop or a WSL link, reports that it cannot be opened, and the pane keeps its listing.
- New setting, off by default: "앱 메뉴를 열 때 Windows 메뉴를 미리 준비(우클릭마다 Windows 확장이 실행됩니다)" (prepare the Windows menu when the app menu opens). When it is on, opening the app menu for a selection also prepares the Windows menu for that selection and keeps it for 10 seconds, so "Windows menu" opens sooner. It runs the Windows shell extensions every time the app menu opens, which is why it is off by default.
- Compressing or extracting a ZIP into a destination that cannot store alternate data streams, such as a WSL folder or a FAT32/exFAT drive, now writes the results without the Zone.Identifier download mark instead of leaving "name:Zone.Identifier" side files. NTFS destinations keep the mark as before.

## 1.7.1 — 2026-12-09

- Copying a file or folder that has alternate data streams (ADS) to a destination that cannot store them, such as a WSL folder or a FAT32/exFAT drive, now copies it without the streams instead of stopping the copy with an unknown error. This includes files downloaded from the internet, which carry the Zone.Identifier mark that Windows adds. The source keeps its streams, and no "name:stream" side files are created at the destination. Destinations that support streams keep them as before.

## 1.7.0 — 2026-12-08

- Deleting is built into ProjectPane. Delete sends the selection to the Recycle Bin and Shift+Delete deletes it permanently (the menu has a "Delete permanently" item). Both ask for confirmation, showing the number of folders and files, and there is no longer a limit on the number of selected items or on the items inside folders. Delete and recycle jobs run in the background, show in the job tray, and can be cancelled; items already deleted are not restored when a delete is cancelled. A delete or recycle job does not start while a copy job is running, and a copy does not start while a delete runs; the dialog says so, and the job can be started again when the other one has finished.
- A folder that contains a link (a junction or symbolic link) cannot be sent to the Recycle Bin. Permanent delete removes such a link itself and never follows it, so the files it points to are left alone. A link, a drive root or an item inside the Recycle Bin chosen directly is not deleted. On a drive without a Recycle Bin the Delete dialog says so and points to Shift+Delete; permanent delete is not limited to fixed drives.
- The job tray is renamed from "Copy jobs" to "Copy and delete jobs". Delete rows show the number of items removed and recycle rows the number sent to the Recycle Bin, with per-item reasons.
- Delete and recycle jobs are recorded in the copy-job folder with header schema 3; copy jobs keep header schema 2 and their records are unchanged byte for byte. After a downgrade, 1.6.0 and 1.6.1 show each delete or recycle job as one damaged record, without replaying it or changing any data; copy history is unaffected.
- The pane menu is grouped (open, clipboard, organize, create, information) with separators. New items: "Open with…" for one selected file, "Run as administrator" for one selected `.exe`, `.bat`, `.cmd` or `.msi` file, and "Other commands ▸", a submenu of the simple commands registered with Windows for the selected item (up to 16; commands that need shell extension handlers and the standard open, print and edit commands are not listed). Commands run through Windows and are outside ProjectPane's job log and recovery.
- New Settings dialog (button next to the language selector). "Default right-click menu" chooses whether a plain right-click opens the ProjectPane menu (default) or the Windows menu, with Shift+right-click opening the other one. A second option shows navigation times in the status bar.
- Right-click the Back or Forward button to see the whole history of the tab and jump to any entry.
- Opening a folder by double-click or Enter no longer asks the app first, which saves a round trip. Names that Windows treats specially (reserved device names, trailing dots or spaces) still go through the previous path.
- Going back or forward shows the rows that were on screen the last time you were in that folder (up to two pages, with the scroll position) immediately while the folder is read again, and swaps in the fresh listing when it is ready.
- Notices (errors, launch messages, tab and selection-limit notices) float over the list instead of pushing it down; each can be closed and status notices disappear after 6 seconds. "Reading…" appears as an overlay only if reading takes more than 150 ms, and the "no automatic refresh" notice moved to the status bar.
- A pane reuses its waiting folder-reading helper process for the next folder instead of starting a new one (kept for 2 seconds after the previous listing; the number of helper processes is unchanged).
- Automatic refresh of watched folders is calmer. Returning to the window no longer re-reads panes that are being watched, a burst of change signals produces one read after things settle (at the latest after 3 seconds), and after a file operation watched panes show the result as soon as the change is reported (changes are read at once for the next 1.5 seconds) while only panes that are not watched are refreshed directly. A "Changes detected" notice appears in the status bar meanwhile. A change to permissions alone no longer triggers a refresh.
- The Windows menu is built on one dedicated thread. If you have used the Windows menu before, it is prepared in the background about 3 seconds after the first listing and the last input, so the first menu opens sooner. Selections for "Show in Explorer" and copy capture are resolved in one batch.
- With diagnostics enabled in Settings, the status bar shows the navigation time, the time to the first batch of rows and the number of reads, for example `Navigate 42 ms · First batch 31 ms · Reads 3`.
- The navigation-time readout only counts actions that really load a folder; opening a file or a failed open no longer leaves a stale start time behind.

## 1.6.1 — 2026-12-08

- Backspace in the file list goes back to the previous folder. In the address bar and other inputs it still edits text, and with a name filter active it erases the filter first. It is ignored during IME composition and while a dialog is open.
- The mouse back and forward buttons go back and forward in the pane under the pointer.
- Going up to the parent folder focuses and selects the folder you came from.
- Removed the "history limit of 32" banner from the navigation bar. The limit of 32 entries is unchanged.
- Navigating in one pane no longer makes the other panes re-read their folders. When the set of watched folders changes, only the newly watched folders are read again.
- Files open with the Windows default action from their own folder. This fixes file types whose default action is not "open" and programs that expect to start in the file's folder.
- A file type with no associated program opens the Windows "Open with" dialog.
- A second launch requested while one is in progress waits up to 3 seconds (up to 4 waiting) instead of being refused at once.
- Launch failures now show their own messages (no associated app, cancelled, not found, no permission, still in progress, still waiting) instead of a folder-reading error.
- The window title shows the version and release date, for example `ProjectPane 1.6.1 · 2026-12-08`. The date is read at build time from this file's version heading.
- While a folder is refreshed in the background, a double-click or Enter is kept for up to 3 seconds and opens the item when the refresh finishes (the status bar shows "Opening: <name>"), a click selects the row, the context menu stays usable and its item is kept for up to 3 seconds and runs after the refresh on the items it was chosen for (the status bar shows "Waiting to run: <item>"), and the sort and filter controls stay enabled and a change to them is kept for up to 3 seconds and applied after the refresh. If the refresh does not finish within 3 seconds, the kept action is not run and a message says so; a menu item is also not run, with a message, when the list or the selection changed before the refresh finished.
- Shift+right-click on a file, or Ctrl+Shift+F10, opens the Windows shell menu directly. Until the menu shows, a "Preparing the Windows menu…" notice appears at the pointer for Shift+right-click and at the focused row for Ctrl+Shift+F10.


## 1.6.0 — 2026-12-07

- Faster copy jobs. Each copy prepares up to 64 entries at a time and records them with one shared journal sync instead of one sync per file, and copied files are no longer flushed one by one, matching Explorer. Measured on the validation PC: 600 small files from an SSD to an HDD in 2.3 s instead of 46.7 s, a 2,051-file tree in 17.5 s instead of 162.5 s, and small-file copies between Windows and WSL 80–84% faster. Large files on an HDD are unchanged.
- Up to 8 copy workers when both sides are WSL or local NTFS without seek penalty; 1 for hard disks, network shares, FAT, removable drives or when detection fails.
- Files of 64 KiB or more use Windows CopyFile2 from local NTFS or WSL to local NTFS, and to WSL for sources without named streams, with the source identity, the stream inventory and the target's newness checked; everything else uses the existing byte copy. Folders are listed by handle and each child is checked against its listing.
- The copy tray shows copied size and rate at once; the total and remaining time appear when a read-only size scan finishes. A "Problems only" view lists failed and needs-review items, with HRESULT texts.
- Durability change: after abrupt power loss during or shortly after a copy, some files recorded as copied can be empty or partial, and the record cannot tell which. The source is untouched; delete the copied targets, or copy into a new folder, and copy again. Copying again with skip-existing keeps the damaged files.
- Under skip-existing, target names that differ only in letter case are skipped and the job continues, as in 1.5.3; under fail-on-existing the job stops. On WSL sources the reported creation time is no longer compared after the copy, because the WSL provider changes it on a file's first read.
- Cross-volume folder moves finish after the Shell removes the settled source folders, and settled folders are scanned once.
- Copy journals now use header schema 2. 1.6.0 still reads 1.5.3 history; a 1.5.3 build shows a 1.6.0 job as a damaged diagnostic without replaying it or changing any data.


## 1.5.3 — 2026-11-16

- Added project-root type icons and badges, including native detection of mapped network drives; unknown drives are not labeled local.
- Added persistent project-tab ordering by drag-and-drop or Ctrl+Shift+Left/Right, with cancellation and keyboard access.
- Preserved active projects, existing manifest compatibility and atomic save safeguards. Stale order updates are rejected; uncertain acknowledgements recover by reading the saved catalog.


## 1.5.2 — 2026-11-13

- Added a Korean/English language selector with immediate switching and a saved preference. Existing users keep Korean by default.
- Localized app menus, file actions, project and favorite management, updates, status messages and accessibility labels. User file names and paths are unchanged.
- Windows shell menus and external application dialogs continue to use their own language settings.


## 1.5.1 — 2026-11-13

- 폴더 선택 시에도 삭제 버튼과 우클릭 메뉴에서 휴지통 작업을 요청할 수 있습니다. 확인과 원본 검증을 유지하며 영구 삭제로 대체하지 않습니다.
- 우클릭 메뉴의 `Windows 메뉴 (시험)`을 `Windows 메뉴`로 정리했습니다.
- 지원하지 않는 잘라내기·이동 준비 조건에서는 이유를 알리고 복사로 진행하거나 취소할 수 있습니다. 이미 실행했거나 결과가 불확실한 작업은 자동 재실행하지 않습니다.
- 이름·유형·크기·수정한 날짜 열 너비를 드래그 또는 키보드로 조절하고 패널별로 저장합니다. 경계선을 두 번 클릭하면 기본 너비로 돌아갑니다.

## 1.5.0 — 2026-11-11

- 프로젝트 편집에서 이름과 루트 경로를 변경할 수 있습니다.
- 새 탭과 빈 패널은 프로젝트 루트에서 시작합니다.
- 주소창 상대경로와 상대경로 복사는 프로젝트 루트 기준으로 동작합니다.
- 루트를 바꿔도 기존 탭·프리셋의 실제 폴더 위치를 보존합니다.
- WSL 경로의 대소문자와 저장 중 중단된 루트 변경의 복구를 보강했습니다.


현재 소스의 기능 변화를 요약합니다. 과거 개발 이력이나 배포 자산은 이 소스 사본에 포함하지 않습니다.

## 1.4.0 — 2026-11-09

- 디스크 기반 복사 선택 캡처와 비동기 복사 작업, 점진적 폴더 탐색 및 페이지별 결과 조회. 기존 복사 선택·하위 결과의 총 개수 제한을 제거하고 요청 크기는 제한합니다.
- 복사 진행·취소·부분 완료·기록 불확실성을 별도로 표시하며 기존 대상을 덮어쓰거나 불명 작업을 자동 재실행하지 않습니다.
- 지원 대상에서 파일 ADS·기본 시간·일반 속성을 보존합니다. ADS 미지원 대상으로는 해당 파일 생성 전에 거부하며 링크·재분석 지점·특수 파일은 거부합니다.
- 목록 필터 입력, ASCII 자연 정렬과 다중 선택 해석의 응답 개선. 실제 원격 NAS 및 Explorer 물리 입력·클립보드 왕복 완료를 주장하지 않습니다. 후자는 네이티브 입력/클립보드 접근 제한으로 막혀 있습니다.
- 자세한 결과·남은 한계는 [대용량 복사 검증 기록](docs/large-copy-validation-20261109.md)을 참고하세요. 최종 서명 패키지와 공개 다운로드·업데이트 feed 검증을 완료했습니다. [최종 배포 검증](docs/release-1.4.0-validation.md)과 [공개 릴리스](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.4.0)를 참고하세요.

## 1.3.0 — 2026-11-01

- 업데이트 확인 버튼과 시작 후 비동기 하루 한 번 확인. 상시 polling과 강제 설치 없음.
- 설치형만 다운로드·서명/버전 검증 후 사용자 선택으로 설치. ZIP/확인 불가 실행은 릴리스 안내만 제공.
- 파일 작업 완료/정상 취소, 결과·프로젝트 저장 ACK, 창 상태 저장과 worker 종료 확인 후 설치 인계. 불확실한 종료/저장과 미저장 결과는 설치 차단.
- NSIS 인계 시 짧은 호스트 종료 경합을 제한된 대기로 처리. 진행 중 앱 강제 종료·다운그레이드·사용자 데이터 삭제 없음.
- 실제 패키지에 MIT·제3자 고지·정확한 MPL 소스 위치·NSIS 및 WebView2 SDK 고지 포함.
- 기존 메모리·Windows 11·실제 IME/Explorer 검증 한계 유지.

## 1.2.1

- 활성 파일 목록에서 입력하면 파일명 필터를 새 검색어로 시작하고 포커스를 옮깁니다. Esc는 필터를 비우고 목록으로 돌아옵니다. 입력칸·모달·IME 조합·Ctrl/Alt/Meta 단축키를 가로채지 않습니다.
- 새 탭과 새로 표시한 빈 패널은 현재 프로젝트 루트에서 시작합니다. 기존 경로·명시적 선택·닫은 탭 및 프로젝트 복원은 유지합니다.
- 공개 준비용 MIT·제3자 고지와 합성 경로 예시를 제공합니다. 제품 기능·버전은 유지합니다.

## 1.2.0

- 단일·다중 선택 ZIP 압축과 ZIP 새 폴더 해제, 설치된 압축 앱으로 전달.
- 상시 파일 작업 패널 대신 상단 버튼의 진행·취소·결과 창.
- UNC/WSL 복사와 확장 UNC 드롭 경로 처리. 실제 파일명의 퍼센트 인코딩 형태는 디코딩하지 않음.
- 로컬 고정 NTFS 일반 폴더에 한정한 다른 드라이브 이동.
- 같은 WSL 배포판·볼륨 안 원본 핸들 기반 rename 이동. Windows↔WSL·다른 배포판 이동 차단 유지.

## 1.1.0

- 빈 공간 드래그 영역 선택, 기존 파일 행 드래그 유지.
- 프로젝트·탭·즐겨찾기·최근 폴더를 사용하는 빠른 이동.
- 닫은 탭 복원과 탭 닫기 보호. 목록·watcher를 보존하지 않는 제한된 이력.

## 1.0.0 및 이전

- 비충돌 복사의 중복 확인 제거, 충돌 때 건너뛰기·다른 이름 복사.
- 이름·확장자 분리, 확장자 변경 시 확인.
- 취소·부분 성공·불명 결과의 구분과 재시작 후 불명 작업 자동 재실행 방지.
- 간결한 패널 UI, 즐겨찾기, 경로 텍스트 복사, 선택 강조, Shell 메뉴 선택 옵션.
- 기존 연속 8시간 기능 검사 통과. 대용량 반복 메모리 250 MiB 목표 초과는 알려진 이슈이며 통과로 간주하지 않음.
